import { createAddress } from "./address.js";
import { createAsk } from "./ask.js";
import { builder } from "./dom.js";
import { createFreshness } from "./freshness.js";
import { hashForAction } from "./go.js";
import { createGoTo, goToTargets, listedProjects } from "./goto.js";
import { createGoToLive } from "./goto-live.js";
import { createKeep } from "./keep.js";
import { keyHints, keyTable } from "./keys.js";
import { createNewProject } from "./new-project.js";
import { createNotices } from "./notices.js";
import { createOverlays } from "./overlays.js";
import { createPageActs } from "./page-acts.js";
import { createPages } from "./pages.js";
import { PLACES, checkPlaces, projectTabs } from "./places.js";
import { createPool } from "./pool.js";
import { startPulls } from "./pull.js";
import { formatRoute, matches } from "./route.js";
import { createSections } from "./sections.js";
import { shownGroups } from "./settings.js";
import { createShortcuts } from "./shortcuts.js";
import { createSwitched } from "./switched.js";
import { TERMINAL_AREA } from "./terminal-settings.js";
import { THEME_AREA } from "./theme.js";

export { LAST_PROJECT_KEY } from "./address.js";
export { ACT_DWELL_MS } from "./pool.js";
export { PULL_MS } from "./pull.js";

/** Builds the app frame in a root element and runs it: hash routes, the placement table's
 * pages in the nav, head, tab strip, main column and overlay layer, the key table, and the redraw
 * feed. Text goes by textContent only. Only trusted events act. Input: the environment
 * (document, root, target, location, history, storage, start, timers, modifier, places,
 * session, onLink).
 * Output: the frame with go, key, open, close, feed and the owner's sheets as asks. */
export function createFrame(env) {
  const places = checkPlaces(env.places ?? PLACES);
  const own = env.terminal === undefined ? [THEME_AREA] : [THEME_AREA, TERMINAL_AREA];
  const settings = [...places, ...own.map((area) => ({ route: `settings/${area}`, slot: "main" }))];
  const doc = env.document;
  const mac = env.modifier === "Cmd";
  const table = keyTable(mac);
  const keys = keyHints(table, env.modifier);
  const memory = createKeep(env.storage);
  const address = createAddress({ places, settings, own, history: env.history, storage: env.storage });
  const now = () => env.timers.now?.() ?? performance.now();
  const el = builder(doc);

  const shell = el("div", "frame");
  const nav = el("nav", "frame-nav");
  nav.setAttribute("aria-label", "App");
  const navPages = el("div", "frame-nav-pages");
  const body = el("div", "frame-body");
  const head = el("div", "frame-head");
  const switched = createSwitched({ places, settings, read: env.session?.switches, changed: () => go(env.location.hash) });
  const sections = createSections({ document: doc, storage: env.storage, mac, places, settings, switched, newProject: () => newProject.ask(), terminal: env.terminal, themed: env.themed });
  const { links, tabs, areas } = sections;
  const main = el("main", "frame-main");
  main.setAttribute("tabindex", "-1");
  const layer = el("div", "overlay-layer");
  nav.append(sections.brand, navPages, links, sections.foot);
  body.append(head, tabs, areas, main);
  shell.append(nav, body);
  env.root.append(shell, layer);

  const ask = createAsk({ document: doc, root: env.root, timers: env.timers, changed: () => overlays.cover() });
  const goTo = createGoTo({ document: doc, root: env.root, pick: (target) => run(target), changed: () => { overlays.cover(); live.sync(); }, typed: (text) => live.typed(text) });
  const freshness = createFreshness({ keys });
  const notices = createNotices({ document: doc });
  const pool = createPool({
    document: doc, timers: env.timers, start: env.start, modifier: env.modifier, keys, session: env.session,
    ask, places, memory, freshness, notices, now, at: address.hash,
    changed: () => overlays.cover(),
    draw: (entry, state) => pages.draw(entry, state),
    settled: () => switched.refresh(),
    drawn: (plugin, reply, from) => {
      newProject.start();
      live.drawn(plugin);
      if (from !== null) follow(reply.go, from);
    },
  });
  const act = createPageActs({ document: doc, terminals: env.terminals, ask, route: address.route, go: (hash) => goHash(hash), pool, editor: env.editor });
  const pages = createPages({ document: doc, places, route: address.route, switched, pool, notices, act });
  const overlays = createOverlays({
    document: doc, layer, shell, main, places, route: address.route, pages, pool,
    asking: ask.active,
    busy: () => pool.picking() || goTo.active(),
  });
  const newProject = createNewProject({ route: address.route, pool, open: (hash) => { env.location.hash = hash; } });
  const live = createGoToLive({ document: doc, places, running: pool.all, route: address.route, matches, entryFor: pages.create, release: pool.release, goTo, terminals: env.terminals, listed, go: goHash });
  const key = createShortcuts({
    table, document: doc, location: env.location, history: env.history, route: address.route, switched, overlays, goTo, listed,
    asking: () => ask.active() || pool.picking(),
    newProject: newProject.ask,
  });

  function goHash(hash) {
    while (overlays.closeTop());
    env.location.hash = hash;
  }

  /** Obeys a reply's `go` as a press on a `go:` button would, unless the owner has left the
   * route the press was made on. Inputs: the id, if any, and that route's hash. */
  function follow(id, from) {
    const hash = hashForAction(id);
    if (hash !== null && from === address.hash()) goHash(hash);
  }

  function within(node, root) {
    for (let at = node; at !== null && at !== undefined; at = at.parentNode) if (at === root) return true;
    return false;
  }

  /** Shows the page of a hash. Regions are filled in the order the owner reads them, and the
   * focus moves to the main column when what held it was drawn again. Input: the hash. */
  function go(hash) {
    const held = doc.activeElement;
    const inside = within(held, shell);
    const redrawn = [links, tabs, areas].some((region) => within(held, region));
    const changed = address.read(hash);
    const route = address.route();
    sections.draw(route, body);
    pages.sync("nav", navPages);
    sections.clearMain(main);
    pages.sync("head", head);
    pages.sync("main", main);
    sections.drawMain(route, main);
    newProject.follow();
    pages.mark(navPages);
    live.moved();
    if (changed) main.scrollTop = 0;
    if (redrawn || (inside && !within(held, shell))) main.focus();
  }

  /** What Go to lists: the projects the sidebar drew, the project tabs and the Settings areas,
   * without what is switched off. */
  function listed() {
    const sidebar = pool.find("projects-ui", "nav");
    const projects = listedProjects(sidebar?.last?.kind === "drawn" ? sidebar.last.reply.page : null);
    return switched.reachable(goToTargets(projects, projectTabs(switched.places()), shownGroups(switched.settings())));
  }

  function run(target) {
    if (target.action === "new-project") newProject.ask();
    else if (!live.choose(target)) env.location.hash = formatRoute(target.route);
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
  return { go, key, open: overlays.open, close: overlays.closeTop, feed, refresh: switched.refresh, asks: ask };
}
