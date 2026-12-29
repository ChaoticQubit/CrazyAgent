import { createAsk, NO_DIALOG } from "./ask.js";
import { dispatch, keyHints, keyTable } from "./keys.js";
import { copyForAction, hashForAction } from "./go.js";
import { createGoTo, goToTargets, listedProjects } from "./goto.js";
import { createKeep } from "./keep.js";
import { createMount } from "./mount.js";
import { openPlugin } from "./plugin.js";
import { KEYS_HELP, PLACES, checkPlaces, projectTabs } from "./places.js";
import { formatRoute, matches, parseRoute, withSegment } from "./route.js";
import { createSections } from "./sections.js";
import { openArea, shownGroups } from "./settings.js";
import { THEME_AREA } from "./theme.js";
import { view } from "./view.js";
import { TERMINAL_PLUGINS } from "./terminals.js";

export const LAST_PROJECT_KEY = "crazyagent.last-project";
export const PULL_MS = 500;
export const ACT_DWELL_MS = 300;
const FROZEN = "This page will not update by itself.";
/** The longest after a press that its act may still open the folder dialog. */
export const PRESS_MS = 5_000;
const UNCERTAIN = "We couldn't confirm that change. The page shows what the app has now.";
const PROJECT_ID_MAX = 256;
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
  const settings = [...places, { route: `settings/${THEME_AREA}`, slot: "main" }];
  const doc = env.document;
  const mac = env.modifier === "Cmd";
  const table = keyTable(mac);
  const keys = keyHints(table, env.modifier);
  const memory = createKeep(env.storage);
  const placed = new Map();
  const plugins = new Map();
  const overlays = [];
  let route = parseRoute("");
  let wantsNewProject = false;
  let picking = false;
  const now = () => env.timers.now?.() ?? performance.now();

  function el(tag, cls = "", text = null) {
    const node = doc.createElement(tag);
    if (cls !== "") node.className = cls;
    if (text !== null) node.textContent = text;
    return node;
  }

  const shell = el("div", "frame");
  const nav = el("nav", "frame-nav");
  nav.setAttribute("aria-label", "App");
  const navPages = el("div", "frame-nav-pages");
  const body = el("div", "frame-body");
  const head = el("div", "frame-head");
  const sections = createSections({ document: doc, storage: env.storage, mac, places, settings, newProject: () => newProject() });
  const { links, tabs, areas } = sections;
  const main = el("main", "frame-main");
  main.setAttribute("tabindex", "-1");
  const layer = el("div", "overlay-layer");
  nav.append(sections.brand, navPages, links, sections.foot);
  body.append(head, tabs, areas, main);
  shell.append(nav, body);
  env.root.append(shell, layer);
  const ask = createAsk({ document: doc, root: env.root, timers: env.timers, changed: () => refreshInert() });
  const goTo = createGoTo({ document: doc, root: env.root, pick: (target) => run(target), changed: () => refreshInert() });

  /** Shows the sheet for one ask, named for the screen that asked. Inputs: the plugin, the
   * ask and what the frame adds to it. Output: the owner's choice. */
  function owner(plugin, request, added = {}) {
    const screen = places.find((place) => place.plugin === plugin.name
      && place.page === plugin.page && place.label)?.label;
    const choose = () => env.session.choose(request.ticket);
    return ask.open(request, plugin, choose, { screen, ...added });
  }

  /** Opens the system's folder dialog for a press the owner just made, once per press, and
   * with no press answers no. The pick is the approval, except for an ask that wants a
   * second look, whose sheet then shows the picked folder. Inputs: the plugin and the ask.
   * Output: the owner's choice. */
  async function folder(plugin, request) {
    const press = plugin.press;
    plugin.press = null;
    const just = press !== null && press.handle === plugin.handle && press.route === formatRoute(route)
      && now() - press.at <= PRESS_MS;
    if (!just || picking || ask.active()) return { approve: false };
    picking = true;
    refreshInert();
    const picked = await env.session.choose(request.ticket);
    picking = false;
    refreshInert();
    if (press.handle !== plugin.handle || press.route !== formatRoute(route)) return { approve: false };
    if (picked.failed !== undefined) return owner(plugin, request, { failed: NO_DIALOG });
    if (picked.path === undefined) return { approve: false };
    if (request.review !== false) return owner(plugin, request, { picked: picked.path });
    return { approve: true };
  }

  /** The answer the plugin gets, after the owner answered every ask its call raised. An ask
   * of a call that ended or has no prompt left is declined unshown. Inputs: the plugin, the
   * shell's first answer and hold, which stops the call's clock while one prompt is open.
   * Output: the last answer. */
  async function answered(plugin, first, hold) {
    let answer = await first;
    while (answer.ask !== undefined) {
      const { ticket } = answer.ask;
      const resume = hold();
      let choice = { approve: false };
      if (resume !== null) {
        choice = answer.ask.kind === "folder"
          ? await folder(plugin, answer.ask)
          : await owner(plugin, answer.ask);
        resume();
      }
      answer = await env.session.settle(ticket, choice.approve, choice.key);
    }
    return answer;
  }

  function drawEntry(entry, state) {
    try {
      const shown = state.kind === "drawn" ? state.reply.page : state.page;
      entry.mount.update(view(shown, entry.scope));
      entry.note.textContent = entry.plugin.frozen ? FROZEN : "";
      if (entry.place.slot === "nav") markOpen(entry.wrap);
    } catch (error) {
      entry.note.textContent = `page error ${error.message}`;
    }
  }

  /** Puts the unconfirmed-change notice on a page, or takes it off, as its plugin says.
   * Dismiss closes it and sends nothing, since the host keeps no change for the window.
   * Input: the page entry. */
  function warn(entry) {
    if (entry.plugin.uncertain === (entry.warning !== null)) return;
    if (!entry.plugin.uncertain) {
      entry.wrap.removeChild(entry.warning);
      entry.warning = null;
      return;
    }
    const dismiss = el("button", "btn", "Dismiss");
    dismiss.setAttribute("type", "button");
    const plugin = entry.plugin;
    dismiss.addEventListener("click", (event) => {
      if (event.isTrusted === true) doubt(plugin, false);
    });
    entry.warning = el("div", "frame-notice");
    entry.warning.setAttribute("role", "status");
    entry.warning.append(el("p", "frame-error", UNCERTAIN), dismiss);
    entry.wrap.append(entry.warning);
  }

  function doubt(plugin, uncertain) {
    plugin.uncertain = uncertain;
    for (const entry of plugin.users) warn(entry);
  }

  /** Raises the notice after an act that got no reply, and marks the plugin to draw again
   * once the host answers, since only the host knows whether the change landed. */
  function unconfirmed(plugin) {
    plugin.stale = true;
    plugin.pressed = null;
    doubt(plugin, true);
  }

  function redraw(plugin) {
    if (plugin.handle?.render(keys)) return true;
    plugin.dirty = true;
    return false;
  }

  /** Whether another placed page of the same plugin holds a worker. The workers of one plugin
   * share its session, so the session outlives any one of them. Input: a worker's record. */
  function sibling(plugin) {
    return [...plugins.values()].some((other) => other !== plugin && other.name === plugin.name);
  }

  /** Holds a pick the plugin cannot take yet. A control picked again moves behind the
   * others, so the newest inputs are sent last. Inputs: the plugin, action id and inputs. */
  function holdPick(plugin, id, inputs) {
    plugin.picks.delete(id);
    plugin.picks.set(id, inputs);
  }

  /** Sends the oldest held pick once the plugin can take it. Input: the plugin. Output:
   * whether one started. */
  function sendPick(plugin) {
    const [held] = plugin.picks;
    if (held === undefined || !plugin.handle?.act(...held)) return false;
    plugin.picks.delete(held[0]);
    return true;
  }

  function show(plugin, state) {
    if (state.kind === "drawn" && sendPick(plugin)) {
      plugin.dirty = true;
      return;
    }
    plugin.last = state;
    if (state.kind === "stopped") plugin.picks.clear();
    if (state.kind === "stopped") ask.drop(plugin);
    if (state.kind === "stopped") env.session?.close(plugin.name, false);
    if (state.kind === "drawn") plugin.kinds = [...state.reply.kinds];
    for (const entry of plugin.users) drawEntry(entry, state);
    if (state.kind === "stopped" && plugin.users.size === 0) retire(plugin);
    if (state.kind !== "drawn") return;
    const from = plugin.acted ? plugin.pressed : null;
    if (plugin.acted) {
      plugin.pressed = null;
      dwell(plugin);
    }
    memory.write(plugin.key, state.reply.keep);
    flush(plugin);
    startNewProject();
    if (from !== null) follow(state.reply.go, from);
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

  /** Drops acts for a moment after the draw that follows a plugin's own act, so a second
   * press never lands on a page the owner has not seen. Input: the plugin. */
  function dwell(plugin) {
    plugin.acted = false;
    plugin.quiet = true;
    env.timers.set(() => { plugin.quiet = false; }, ACT_DWELL_MS);
  }

  function flush(plugin) {
    if (plugin.dirty && plugin.handle !== null && plugin.handle.render(keys)) plugin.dirty = false;
  }

  function start(plugin) {
    plugin.last = null;
    plugin.kinds = [];
    plugin.dirty = false;
    plugin.acted = false;
    plugin.pressed = null;
    plugin.picks = new Map();
    plugin.press = null;
    plugin.quiet = false;
    plugin.frozen = false;
    plugin.handle = openPlugin({
      title: plugin.title,
      modifier: env.modifier,
      name: plugin.name,
      page: plugin.page,
      target: plugin.target,
      keep: () => memory.read(plugin.key),
      start: env.start,
      timers: env.timers,
      show: (state) => show(plugin, state),
      settled: () => {
        plugin.acted = true;
        plugin.press = null;
        plugin.dirty ||= !plugin.stale;
        if (sendPick(plugin)) return;
        if (plugin.users.size === 0) retire(plugin);
        else flush(plugin);
      },
      answer: env.session && ((phase, call, hold) => answered(plugin, env.session.answer(plugin.name, phase, call), hold)),
      uncertain: () => unconfirmed(plugin),
    }, keys);
  }

  function reopen(plugin) {
    ask.drop(plugin);
    plugin.handle?.close();
    plugin.handle = null;
    start(plugin);
  }

  function startOrDrop(plugin) {
    try {
      start(plugin);
    } catch (error) {
      plugins.delete(plugin.key);
      throw error;
    }
  }

  function acquire(entry) {
    const { plugin: name, page } = entry.place;
    const key = `${name}|${page}|${entry.target.id ?? ""}`;
    let plugin = plugins.get(key);
    const first = plugin === undefined;
    if (first) {
      plugin = {
        key, name, page, target: entry.target, title: entry.place.label,
        handle: null, users: new Set(), last: null, kinds: [], dirty: false,
        stale: false, uncertain: false,
      };
      plugins.set(key, plugin);
    }
    plugin.users.add(entry);
    entry.plugin = plugin;
    if (first) startOrDrop(plugin);
    else if (plugin.last !== null) drawEntry(entry, plugin.last);
    warn(entry);
  }

  /** Takes a page off its plugin. A plugin no page uses is retired, after its held picks
   * are sent. Input: the page entry. */
  function release(entry) {
    const plugin = entry.plugin;
    plugin.users.delete(entry);
    if (plugin.users.size === 0 && plugin.picks.size === 0) retire(plugin);
  }

  function retire(plugin) {
    if (plugins.get(plugin.key) !== plugin) return;
    plugin.handle?.close();
    plugins.delete(plugin.key);
    ask.drop(plugin);
    if (!sibling(plugin)) env.session?.close(plugin.name, true);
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
    const entry = { id: idOf(index), target: targetOf(place), scope: `pg${index}`, place, wrap, note, mount: null, plugin: null, warning: null };
    entry.mount = createMount(doc, container, {
      retry: () => reopen(entry.plugin),
      act: (id, inputs, pick = false) => {
        if (entry.plugin.quiet && !pick) return false;
        const hash = hashForAction(id);
        if (hash !== null) {
          goHash(hash);
          return true;
        }
        copyForAction(id, doc, entry.note);
        if (TERMINAL_PLUGINS.includes(place.plugin) && env.terminals?.open(id) === true) return true;
        const started = entry.plugin.handle?.act(id, inputs) ?? false;
        if (started) {
          entry.plugin.pressed = formatRoute(route);
          entry.plugin.press = { route: entry.plugin.pressed, handle: entry.plugin.handle, at: now() };
        }
        const holds = !started && pick && entry.plugin.last?.kind === "drawn";
        if (holds) holdPick(entry.plugin, id, inputs);
        else if (!started) flush(entry.plugin);
        return started || holds;
      },
    });
    parent.append(wrap);
    acquire(entry);
    return entry;
  }

  function wanted(slot) {
    const found = [];
    places.forEach((place, index) => {
      if (place.slot === slot && matches(place.route, route)) found.push(index);
    });
    return found;
  }

  function syncRegion(slot, region) {
    const indexes = wanted(slot);
    const ids = new Set(indexes.map(idOf));
    for (const [id, entry] of placed) {
      if (entry.place.slot !== slot || ids.has(id)) continue;
      release(entry);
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
    if (route.name === "settings") route = { name: "settings", area: openArea(route.area === THEME_AREA ? settings : places, route.area) };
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
    markOpen(navPages);
    if (canonical !== before) main.scrollTop = 0;
    if (redrawn || (inside && !within(held, shell))) main.focus();
  }

  function refreshInert() {
    const asking = ask.active();
    if (overlays.length > 0 || asking || picking || goTo.active()) shell.setAttribute("inert", "");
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
    release(top.entry);
    layer.removeChild(top.backdrop);
    refreshInert();
    const next = overlays.at(-1);
    const back = top.opener?.isConnected ? top.opener : next?.close ?? main;
    back.focus();
    return true;
  }

  function listed() {
    const nav = [...plugins.values()].find((plugin) => plugin.name === "projects-ui" && plugin.page === "nav");
    const projects = listedProjects(nav?.last?.kind === "drawn" ? nav.last.reply.page : null);
    return goToTargets(projects, projectTabs(places), shownGroups(settings));
  }

  function startNewProject() {
    if (!wantsNewProject || route.name !== "home") return;
    const home = [...plugins.values()].find((plugin) => plugin.name === "projects-ui" && plugin.page === "projects");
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
    else env.location.hash = formatRoute(target.route);
  }

  const actions = {
    "go-to": () => overlays.length === 0 && goTo.open(listed()),
    "keys-help": () => !goTo.active() && open(KEYS_HELP.plugin, KEYS_HELP.page),
    close: () => goTo.close() || closeTop(),
    "new-project": () => newProject(),
    settings: () => {
      env.location.hash = formatRoute({ name: "settings", area: "accounts" });
      return true;
    },
    history: (key) => {
      if (key === "[") env.history.back();
      else env.history.forward();
      return true;
    },
    tab: (key) => {
      const tab = route.name === "project" ? projectTabs(places)[Number(key) - 1] : undefined;
      if (tab === undefined) return false;
      env.location.hash = formatRoute(withSegment(route, tab.segment));
      return true;
    },
  };
  const LAYERED = new Set(["go-to", "keys-help", "close"]);

  function key(event) {
    if (ask.active() || picking) return false;
    const covered = overlays.length > 0 || goTo.active()
      || doc.querySelector?.(".page-overlay") != null;
    return dispatch(table, event, (action, pressed) => (covered && !LAYERED.has(action) ? false : actions[action](pressed)));
  }

  /** Draws again each plugin whose last reply named one of these kinds, and only those. A
   * plugin still running a call draws once it settles. Input: the kind words. Output: how
   * many plugins started a draw. */
  function feed(kinds) {
    invariant(Array.isArray(kinds) && kinds.every((kind) => typeof kind === "string"), "kinds are text");
    const named = new Set(kinds);
    let started = 0;
    for (const plugin of plugins.values()) {
      if (plugin.kinds.some((kind) => named.has(kind)) && redraw(plugin)) started += 1;
    }
    return started;
  }

  /** Marks the plugins the host will not feed, which their pages say. Input: the refused
   * list of one pull. */
  function freeze(refused) {
    const names = new Set(refused.map((one) => one.plugin));
    for (const plugin of plugins.values()) {
      const frozen = names.has(plugin.name);
      if (frozen === plugin.frozen) continue;
      plugin.frozen = frozen;
      for (const entry of plugin.users) entry.note.textContent = frozen ? FROZEN : "";
    }
  }

  function catchUp() {
    for (const plugin of plugins.values()) {
      if (!plugin.stale) continue;
      plugin.stale = false;
      redraw(plugin);
    }
  }

  /** One pull of the event feed, then the next one armed, so pulls never overlap. A pull the
   * shell refused changes nothing. */
  async function pull() {
    const watched = new Map();
    for (const { name, kinds } of plugins.values()) {
      if (kinds.length > 0) watched.set(name, new Set([...(watched.get(name) ?? []), ...kinds]));
    }
    const watches = [...watched].map(([plugin, kinds]) => ({ plugin, kinds: [...kinds] }));
    try {
      const pulled = await env.session.pull(watches);
      sections.link(pulled.link.state);
      freeze(pulled.refused);
      feed(pulled.kinds);
      if (pulled.link.state === "connected") catchUp();
      env.onLink?.(pulled.link);
    } catch {
      return;
    } finally {
      env.timers.set(pull, PULL_MS);
    }
  }

  if (env.session?.pull) env.timers.set(pull, PULL_MS);
  env.target.addEventListener("hashchange", () => go(env.location.hash));
  env.target.addEventListener("keydown", (event) => key(event));
  go(env.location.hash);
  return { go, key, open, close: closeTop, feed };
}
